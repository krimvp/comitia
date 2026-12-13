//! Copy a verified offline Go snapshot to an empty Rust store in one transaction.
use super::*;
use futures_util::TryStreamExt;
use serde_json::{Value, json};
use std::path::Path;

const FAILED: &str = "snapshot data is inconsistent, unsupported or the destination is not empty";
const PUBLISH: &str = "cannot publish a new SQLite database at the destination";

pub async fn import_sqlite(
    source: &Path,
    cfg: &Config,
) -> std::result::Result<Value, &'static str> {
    let mut snapshot = comitia_sqlite::snapshot(source, true).await?;
    match &cfg.database {
        Database::Postgres { .. } => {
            let store = Store::open(cfg, false).await?;
            copy(&mut snapshot, &store).await.map_err(|_| FAILED)
        }
        Database::Sqlite { path } => {
            if path.symlink_metadata().is_ok() {
                return Err(PUBLISH);
            }
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let temp = tempfile::tempdir_in(parent).map_err(|_| PUBLISH)?;
            let file = temp.path().join("import.db");
            let store = Store::Local(comitia_sqlite::open(&file, true).await?);
            let report = copy(&mut snapshot, &store).await.map_err(|_| FAILED)?;
            if let Store::Local(pool) = store {
                pool.close().await
            }
            comitia_sqlite::native_status(&file, true).await?;
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut name = path.as_os_str().to_owned();
                name.push(suffix);
                if std::fs::symlink_metadata(name).is_ok() {
                    return Err(PUBLISH);
                }
            }
            std::fs::hard_link(file, path).map_err(|_| PUBLISH)?;
            Ok(report)
        }
    }
}

// Source expressions are constant. Insert columns are explicit so a new
// migration cannot silently shift a field. Empty select means identical columns.
const TABLES:&[(&str,&str,&str)]=&[
    ("principals","id,name,admin,created_at",""),
    ("sessions","id,principal_id,parent_id,token_hash,expires_at,revoked_at,created_at",
        "WITH RECURSIVE tree(id,depth) AS (SELECT id,0 FROM sessions WHERE parent_id IS NULL UNION ALL
         SELECT s.id,t.depth+1 FROM sessions s JOIN tree t ON t.id=s.parent_id)
         SELECT s.id,principal_id,parent_id,token_hash,expires_at,revoked_at,created_at FROM sessions s JOIN tree t ON s.id=t.id ORDER BY depth"),
    ("workspaces","id,name,created_at",""),
    ("contexts","id,workspace_id,name,created_at",""),
    ("grants","id,session_id,context_id,parent_grant_id,issuer_session_id,permissions,expires_at,revoked_at,created_at",
        "WITH RECURSIVE tree(id,depth) AS (SELECT id,0 FROM grants WHERE parent_grant_id IS NULL UNION ALL
         SELECT g.id,t.depth+1 FROM grants g JOIN tree t ON t.id=g.parent_grant_id)
         SELECT g.id,session_id,context_id,parent_grant_id,issuer_session_id,permissions,expires_at,revoked_at,created_at FROM grants g JOIN tree t ON t.id=g.id ORDER BY depth"),
    ("tasks","id,context_id,title,body,status,outcome_reason,lease_owner_session_id,lease_instance,lease_label,lease_version,lease_expires_at,lease_token_hash,created_at,updated_at",
        "SELECT t.id,t.context_id,t.title,t.body,t.status,COALESCE(o.reason,''),t.lease_owner_session_id,
         COALESCE(i.instance_id,''),COALESCE(i.label,''),t.lease_version,t.lease_expires_at,t.lease_token_hash,t.created_at,t.updated_at
         FROM tasks t LEFT JOIN task_instances i ON i.task_id=t.id LEFT JOIN task_outcomes o ON o.task_id=t.id"),
    ("task_mutation_receipts","session_id,operation_id,fingerprint,result",""),
    ("messages","id,context_id,session_id,instance_id,instance_label,dedupe_key,body,seq,created_at,envelope,attempt_task_id,attempt_version,attempt_token_hash",
        "SELECT m.id,m.context_id,m.session_id,d.instance_id,COALESCE(i.label,''),d.dedupe_key,m.body,m.seq,
         m.created_at,e.envelope,a.task_id,a.lease_version,a.claim_token_hash FROM messages m
         LEFT JOIN message_instances i ON i.message_id=m.id
         JOIN message_dedupe_scopes d ON d.message_id=m.id AND d.instance_id=COALESCE(i.instance_id,'')
          AND d.context_id=m.context_id AND d.session_id=m.session_id
         LEFT JOIN message_envelopes e ON e.message_id=m.id
         LEFT JOIN message_task_attempts a ON a.message_id=m.id"),
    ("acks","session_id,context_id,instance_id,seq,updated_at",
        "SELECT session_id,context_id,'',seq,updated_at FROM acks UNION ALL
         SELECT session_id,context_id,instance_id,seq,updated_at FROM instance_acks"),
    ("context_parents","context_id,parent_context_id,task_id,creator_session_id,parent_readable",""),
    ("context_creators","context_id,creator_grant_id,creating_grant_id",""),
    ("context_archives","context_id,archived_at",""),
    ("refs","id,context_id,kind,uri,created_at",""),
    ("instance_presence","session_id,context_id,instance_id,label,last_seen,resume",""),
];

fn field(column: &str, position: usize) -> String {
    let p = format!("${position}");
    match column {
        "admin" | "parent_readable" => format!("CAST({p} AS INTEGER)=1"),
        "seq" | "permissions" | "lease_version" => format!("CAST({p} AS BIGINT)"),
        "attempt_version" => format!("CAST(NULLIF({p},'') AS BIGINT)"),
        "parent_id"
        | "parent_grant_id"
        | "lease_owner_session_id"
        | "task_id"
        | "attempt_task_id"
        | "attempt_token_hash"
        | "resume"
        | "envelope" => format!("NULLIF({p},'')"),
        "lease_expires_at" | "revoked_at" => format!("CASE WHEN {p}='' THEN NULL ELSE ts({p}) END"),
        _ if column.ends_with("_at") || column == "last_seen" => format!("ts({p})"),
        _ => p,
    }
}

async fn copy(source: &mut sqlx::SqliteConnection, store: &Store) -> Result<Value> {
    let valid:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key='bootstrap' AND value='done')
         AND EXISTS(SELECT 1 FROM principals WHERE admin=1)
         AND NOT EXISTS(SELECT 1 FROM messages GROUP BY context_id HAVING min(seq)<>1 OR max(seq)<>count(*))
         AND NOT EXISTS(SELECT 1 FROM message_envelopes WHERE NOT json_valid(envelope))
         AND NOT EXISTS(SELECT 1 FROM task_mutation_receipts WHERE NOT json_valid(result))")
        .fetch_one(&mut *source).await?;
    if !valid {
        return Err(Error::Invalid);
    }
    let mut db = store.begin(true).await?;
    let mut counts = json!({});
    for &(name, columns, select) in TABLES {
        if db
            .one(&format!("SELECT 1 FROM {name} LIMIT 1"), &[])
            .await?
            .is_some()
        {
            return Err(Error::Conflict);
        }
        let count_sql = format!("SELECT COUNT(*) FROM {name}");
        let mut expected: i64 = sqlx::query_scalar(&count_sql)
            .fetch_one(&mut *source)
            .await?;
        if name == "acks" {
            expected += sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM instance_acks")
                .fetch_one(&mut *source)
                .await?
        }
        let fields = columns
            .split(',')
            .enumerate()
            .map(|(i, c)| field(c, i + 1))
            .collect::<Vec<_>>()
            .join(",");
        let insert = format!("INSERT INTO {name}({columns}) VALUES({fields})");
        let default = format!("SELECT {columns} FROM {name}");
        let mut rows =
            sqlx::query(if select.is_empty() { &default } else { select }).fetch(&mut *source);
        while let Some(row) = rows.try_next().await? {
            let row = Row::Local(row);
            let mut values = Vec::new();
            for (i, column) in columns.split(',').enumerate() {
                let v = row.optional(i)?.unwrap_or_default();
                let v = if !v.is_empty() && (column.ends_with("_at") || column == "last_seen") {
                    timestamp(parse_time(&v)?)
                } else {
                    v
                };
                values.push(v);
            }
            let params: Vec<_> = values.iter().map(String::as_str).collect();
            db.exec(&insert, &params).await?;
        }
        if db
            .one(&count_sql, &[])
            .await?
            .ok_or(Error::Internal)?
            .num(0)?
            != expected
        {
            return Err(Error::Invalid);
        }
        counts[name] = json!(expected);
    }
    if db.one("SELECT 1 FROM acks a WHERE seq > (SELECT COALESCE(max(seq),0) FROM messages WHERE context_id=a.context_id) LIMIT 1",&[]).await?.is_some(){return Err(Error::Invalid)}
    db.commit().await?;
    Ok(json!({"imported":counts}))
}
