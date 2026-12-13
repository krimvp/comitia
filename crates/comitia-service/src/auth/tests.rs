use super::*;
use crate::{Service, Store, now};
use comitia_config::{Config, Database};
use tempfile::TempDir;

struct Fixture {
    _dir: TempDir,
    svc: Service,
    owner: String,
    cid: String,
}
impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(
            &Config {
                production: false,
                database: Database::Sqlite {
                    path: dir.path().join("test.db"),
                },
            },
            true,
        )
        .await
        .unwrap();
        let svc = Service::new(db);
        let owner = svc.bootstrap("admin", 3600).await.unwrap()["credential"]["Token"]
            .as_str()
            .unwrap()
            .to_owned();
        let workspace = svc
            .call(&owner, "workspaces/create", json!({"name":"workspace"}))
            .await
            .unwrap();
        let context = svc
            .call(
                &owner,
                "contexts/create",
                json!({"create_context":{
                    "workspace_id":workspace["workspace"]["id"],"name":"team"
                }}),
            )
            .await
            .unwrap();
        let cid = context["context"]["id"].as_str().unwrap().to_owned();
        Self {
            _dir: dir,
            svc,
            owner,
            cid,
        }
    }

    async fn observer(&self) -> Value {
        self.svc
            .call(
                &self.owner,
                "contexts/assign",
                json!({
                    "name":"observer","ttl_seconds":600,"role":"observer","context_id":self.cid
                }),
            )
            .await
            .unwrap()
    }
    async fn child(&self, parent_readable: bool) -> Value {
        self.svc
            .call(
                &self.owner,
                "contexts/create-child",
                json!({"child_context":{
                    "name":"child","parent_context_id":self.cid,"parent_readable":parent_readable
                }}),
            )
            .await
            .unwrap()["context"]["id"]
            .clone()
    }
}

#[tokio::test]
async fn inherited_read_never_grants_posting_or_private_access() {
    let f = Fixture::new().await;
    let issued = f.observer().await;
    let observer = issued["token"].as_str().unwrap();
    let private = f.child(false).await;
    let shared = f.child(true).await;
    let children = f
        .svc
        .call(observer, "contexts/children", json!({"context_id":f.cid}))
        .await
        .unwrap();
    assert_eq!(children["contexts"].as_array().unwrap().len(), 2);
    assert_eq!(
        f.svc
            .call(observer, "contexts/get", json!({"context_id":private}))
            .await
            .err(),
        Some(Error::Forbidden)
    );
    let access = f
        .svc
        .call(observer, "contexts/access", json!({"context_id":shared}))
        .await
        .unwrap();
    assert_eq!(access["grants"], json!([]));
    assert_eq!(access["can_post"], false);
    let list = f
        .svc
        .call(
            observer,
            "participants/list",
            json!({"context_id":shared,"page":true}),
        )
        .await
        .unwrap();
    assert_eq!(
        list["participant_page"]["participants"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.svc
        .call(
            &f.owner,
            "grants/revoke",
            json!({"grant_id":issued["grant"]["id"]}),
        )
        .await
        .unwrap();
    assert_eq!(
        f.svc
            .call(observer, "contexts/access", json!({"context_id":shared}))
            .await
            .err(),
        Some(Error::Forbidden)
    );
}

#[tokio::test]
async fn one_concurrent_role_assignment_wins_and_archive_blocks_writes() {
    let f = Fixture::new().await;
    let observer = f.observer().await;
    let cid = f.child(false).await;
    let req = json!({"session_id":observer["grant"]["session_id"],"role":"facilitator","ttl_seconds":300,"context_id":cid});
    let (a, b) = tokio::join!(
        f.svc.call(&f.owner, "contexts/assign", req.clone()),
        f.svc.call(&f.owner, "contexts/assign", req.clone())
    );
    let (ok, failed) = if a.is_ok() { (a, b) } else { (b, a) };
    assert!(ok.unwrap().get("token").is_none());
    assert_eq!(failed.err(), Some(Error::Conflict));
    let human = observer["token"].as_str().unwrap();
    let body = json!({"context_id":cid});
    let access = f
        .svc
        .call(human, "contexts/access", body.clone())
        .await
        .unwrap();
    assert_eq!(access["can_post"], true);
    f.svc
        .call(&f.owner, "contexts/archive", body.clone())
        .await
        .unwrap();
    let access = f
        .svc
        .call(human, "contexts/access", body.clone())
        .await
        .unwrap();
    assert_eq!(access["can_post"], false);
    assert_eq!(
        f.svc.call(&f.owner, "contexts/assign", req).await.err(),
        Some(Error::Invalid)
    );
}

#[tokio::test]
async fn expired_issuer_or_cyclic_grant_denies_visibility_even_to_admin() {
    let f = Fixture::new().await;
    let issued = f.observer().await;
    let sid = issued["grant"]["session_id"].as_str().unwrap();
    let mut tx = f.svc.0.begin(true).await.unwrap();
    let admin = authenticate(&mut tx, &f.owner).await.unwrap();
    let observer = authenticate(&mut tx, issued["token"].as_str().unwrap())
        .await
        .unwrap();
    assert!(has_direct(&mut tx, sid, &f.cid, READ).await.unwrap());
    let expiry = timestamp(tx.now);
    tx.exec(
        "UPDATE sessions SET expires_at=ts($1) WHERE id=$2",
        &[&expiry, &admin.sid],
    )
    .await
    .unwrap();
    assert_eq!(
        authenticate(&mut tx, &f.owner).await.err(),
        Some(Error::Unauthenticated)
    );
    assert_eq!(
        require(&mut tx, &observer, &f.cid, READ).await,
        Err(Error::Forbidden)
    );
    tx.exec(
        "UPDATE sessions SET expires_at=ts($1) WHERE id=$2",
        &[&timestamp(admin.expires), &admin.sid],
    )
    .await
    .unwrap();
    tx.exec(
        "UPDATE grants SET parent_grant_id=id WHERE context_id=$1",
        &[&f.cid],
    )
    .await
    .unwrap();
    assert_eq!(
        require(&mut tx, &admin, &f.cid, READ).await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        require(&mut tx, &observer, &f.cid, READ).await,
        Err(Error::Forbidden)
    );
}

#[tokio::test]
async fn delegation_is_atomic_restricted_and_revoked_through_the_chain() {
    let f = Fixture::new().await;
    let expiry = timestamp(now() + chrono::TimeDelta::minutes(5));
    let request = |permissions| {
        json!({"delegate":{
            "principal_name":"agent","ttl_seconds":600,
            "grants":[{"context_id":f.cid,"permissions":permissions,"expires_at":expiry}]
        }})
    };
    assert_eq!(
        f.svc
            .call(&f.owner, "sessions/delegate", request(FACILITATOR))
            .await
            .err(),
        Some(Error::Invalid)
    );
    let mut tx = f.svc.0.begin(false).await.unwrap();
    assert_eq!(
        tx.one("SELECT COUNT(*) FROM principals", &[])
            .await
            .unwrap()
            .unwrap()
            .num(0)
            .unwrap(),
        1
    );
    tx.commit().await.unwrap();

    let user = f
        .svc
        .call(&f.owner, "sessions/delegate", request(READ | GRANT))
        .await
        .unwrap();
    let user_token = user["credential"]["token"].as_str().unwrap();
    let delegate = |permissions| {
        json!({"delegate":{
            "principal_name":"subagent","ttl_seconds":450,
            "grants":[{"context_id":f.cid,"permissions":permissions,"expires_at":expiry}]
        }})
    };
    assert_eq!(
        f.svc
            .call(user_token, "sessions/delegate", delegate(WRITE))
            .await
            .err(),
        Some(Error::Forbidden)
    );
    let child = f
        .svc
        .call(user_token, "sessions/delegate", delegate(READ))
        .await
        .unwrap();
    let child_token = child["credential"]["token"].as_str().unwrap();
    let context = json!({"context_id":f.cid});
    f.svc
        .call(child_token, "contexts/get", context.clone())
        .await
        .unwrap();
    f.svc
        .call(
            &f.owner,
            "grants/revoke",
            json!({"grant_id":user["grants"][0]["id"]}),
        )
        .await
        .unwrap();
    assert_eq!(
        f.svc
            .call(child_token, "contexts/get", context.clone())
            .await
            .err(),
        Some(Error::Forbidden)
    );
    f.svc
        .call(
            &f.owner,
            "sessions/revoke",
            json!({"session_id":user["credential"]["session"]["id"]}),
        )
        .await
        .unwrap();
    assert_eq!(
        f.svc.call(child_token, "contexts/get", context).await.err(),
        Some(Error::Unauthenticated)
    );
}

#[tokio::test]
async fn separate_grants_cannot_be_combined_for_delegation() {
    let f = Fixture::new().await;
    let observer = f.observer().await;
    let sid = &observer["grant"]["session_id"];
    let human = observer["token"].as_str().unwrap();
    let expiry = timestamp(now() + chrono::TimeDelta::minutes(2));
    let grant = |mask| {
        json!({"grant":{"session_id":sid,"context_id":f.cid,
        "permissions":mask,"expires_at":expiry}})
    };
    f.svc
        .call(&f.owner, "grants/create", grant(GRANT))
        .await
        .unwrap();
    assert_eq!(
        f.svc.call(human, "grants/create", grant(READ)).await.err(),
        Some(Error::Forbidden)
    );
    assert_eq!(
        f.svc
            .call(&f.owner, "grants/create", grant(FACILITATOR))
            .await
            .err(),
        Some(Error::Invalid)
    );
    f.svc
        .call(&f.owner, "grants/create", grant(GRANT | READ))
        .await
        .unwrap();
    let delegated = f
        .svc
        .call(human, "grants/create", grant(READ))
        .await
        .unwrap();
    assert!(
        !delegated["grant"]["parent_grant_id"]
            .as_str()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn creator_revocation_archives_child_for_independent_observers() {
    let f = Fixture::new().await;
    let cid = f.child(false).await;
    let req = json!({"context_id":cid});
    let reviewer = f
        .svc
        .call(
            &f.owner,
            "contexts/assign",
            json!({
                "context_id":cid,"name":"reviewer","role":"facilitator","ttl_seconds":300
            }),
        )
        .await
        .unwrap();
    let human = reviewer["token"].as_str().unwrap();
    let owner_access = f
        .svc
        .call(&f.owner, "contexts/access", req.clone())
        .await
        .unwrap();
    let grant = &owner_access["grants"][0]["id"];
    f.svc
        .call(&f.owner, "grants/revoke", json!({"grant_id":grant}))
        .await
        .unwrap();
    assert_eq!(
        f.svc
            .call(&f.owner, "contexts/get", req.clone())
            .await
            .err(),
        Some(Error::Forbidden)
    );
    let child = f
        .svc
        .call(human, "contexts/get", req.clone())
        .await
        .unwrap();
    assert_eq!(child["context"]["archived"], true);
    let access = f.svc.call(human, "contexts/access", req).await.unwrap();
    assert_eq!(access["can_post"], false);
}

#[tokio::test]
async fn ledger_drift_stops_live_reads_writes_and_readiness() {
    let f = Fixture::new().await;
    assert!(f.svc.ready().await);
    let mut tx = f.svc.0.begin(true).await.unwrap();
    tx.exec(
        "UPDATE _sqlx_migrations SET checksum=x'01' WHERE version=1",
        &[],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(!f.svc.ready().await);
    assert!(f.svc.0.begin(true).await.is_err());
    assert!(f.svc.0.begin(false).await.is_err());
}

#[tokio::test]
async fn audit_scopes_delegation_revocation_and_system_events() {
    let f = Fixture::new().await;
    let issued = f.observer().await;
    let observer = issued["token"].as_str().unwrap();
    for req in [json!({}), json!({"context_id":f.cid})] {
        assert_eq!(
            f.svc.call(observer, "audit/list", req).await.err(),
            Some(Error::Forbidden)
        );
    }
    let expiry = timestamp(now() + chrono::TimeDelta::minutes(5));
    let user = f
        .svc
        .call(
            &f.owner,
            "sessions/delegate",
            json!({"delegate":{
                "principal_name":"worker","ttl_seconds":600,
                "grants":[{"context_id":f.cid,"permissions":READ,"expires_at":expiry}]
            }}),
        )
        .await
        .unwrap();
    let gid = &user["grants"][0]["id"];
    let sid = &user["credential"]["session"]["id"];
    f.svc
        .call(&f.owner, "grants/revoke", json!({"grant_id":gid}))
        .await
        .unwrap();
    let audit = f
        .svc
        .call(&f.owner, "audit/list", json!({"context_id":f.cid}))
        .await
        .unwrap();
    let events = audit["events"].as_array().unwrap();
    for op in ["sessions/delegate", "grants/revoke"] {
        assert!(
            events
                .iter()
                .any(|e| e["operation"] == op && e["subject_id"] == *gid)
        );
    }
    let first = f
        .svc
        .call(&f.owner, "audit/list", json!({"limit":1}))
        .await
        .unwrap();
    assert_eq!(first["events"][0]["operation"], "bootstrap");
    assert_eq!(first["has_more"], true);
    let system = f
        .svc
        .call(
            &f.owner,
            "audit/list",
            json!({"after_id":first["next_after"]}),
        )
        .await
        .unwrap();
    let system = system["events"].as_array().unwrap();
    assert!(
        system
            .iter()
            .any(|e| e["operation"] == "sessions/delegate" && e["subject_id"] == *sid)
    );
    assert!(system.iter().all(|e| e["subject_id"] != *gid));
    assert_eq!(
        f.svc
            .call(
                &f.owner,
                "audit/list",
                json!({"after_id":audit["next_after"]})
            )
            .await
            .err(),
        Some(Error::Invalid)
    );
}

#[tokio::test]
async fn session_lineage_limits_native_federated_and_indirect_authority() {
    let f = Fixture::new().await;
    let issued = f.observer().await;
    let sid = issued["grant"]["session_id"].as_str().unwrap();
    let raw = issued["token"].as_str().unwrap();
    let mut db = f.svc.0.begin(true).await.unwrap();
    let owner = authenticate(&mut db, &f.owner).await.unwrap();
    let deadline = (db.now + chrono::Duration::minutes(20)).timestamp() as u64;
    let end = db.now + chrono::Duration::minutes(1);

    // Rehearse a restored chain where the recorded parent was shortened or
    // revoked but the child row and an independently issued grant survived.
    db.exec("INSERT INTO sessions(id,principal_id,parent_id,token_hash,expires_at,created_at)
        SELECT 'intermediate',principal_id,parent_id,$1,ts($2),created_at FROM sessions WHERE id=$3",
        &[&crate::hash(&crate::token()),&timestamp(end),sid]).await.unwrap();
    db.exec(
        "UPDATE sessions SET parent_id='intermediate' WHERE id=$1",
        &[sid],
    )
    .await
    .unwrap();
    assert_eq!(authenticate(&mut db, raw).await.unwrap().expires, end);
    assert_eq!(
        federated(&mut db, sid.into(), deadline)
            .await
            .unwrap()
            .expires,
        end
    );
    assert!(has_direct(&mut db, sid, &f.cid, READ).await.unwrap());
    db.exec(
        "UPDATE sessions SET revoked_at=ts($1) WHERE id='intermediate'",
        &[&timestamp(db.now)],
    )
    .await
    .unwrap();
    assert_eq!(
        authenticate(&mut db, raw).await.err(),
        Some(Error::Unauthenticated)
    );
    assert_eq!(
        federated(&mut db, sid.into(), deadline).await.err(),
        Some(Error::Unauthenticated)
    );
    assert!(!has_direct(&mut db, sid, &f.cid, READ).await.unwrap());
    assert!(has_direct(&mut db, &owner.sid, &f.cid, READ).await.unwrap());
    let assign = json!({"session_id":sid,"context_id":f.cid,"role":"facilitator","ttl_seconds":20});
    assert_eq!(
        dispatch(&mut db, &owner, "contexts/assign", assign)
            .await
            .err(),
        Some(Error::Forbidden)
    );
    let grant = json!({"grant":{"session_id":sid,"context_id":f.cid,"permissions":READ,
                              "expires_at":timestamp(end)}});
    assert_eq!(
        dispatch(&mut db, &owner, "grants/create", grant)
            .await
            .err(),
        Some(Error::Forbidden)
    );
    db.exec(
        "UPDATE sessions SET revoked_at=NULL,parent_id=$1 WHERE id='intermediate'",
        &[sid],
    )
    .await
    .unwrap();
    assert_eq!(
        authenticate(&mut db, raw).await.err(),
        Some(Error::Unauthenticated)
    );
    assert!(!has_direct(&mut db, sid, &f.cid, READ).await.unwrap());
}

#[tokio::test]
async fn registered_native_agent_rotation_and_lifecycle() {
    let f = Fixture::new().await;
    let create = json!({"name":"reviewer","owner":"Security","mode":"native","role":"reader","context_id":f.cid});
    let agent = f
        .svc
        .call(&f.owner, "agents/create", create.clone())
        .await
        .unwrap();
    let sid = &agent["session_id"];
    let secret = agent["token"].as_str().unwrap();
    let access = json!({"context_id":f.cid});
    let send = json!({"context_id":f.cid,"message":{"body":"test","dedupe_key":"native"}});
    assert_eq!(
        f.svc.call(secret, "agents/create", create).await,
        Err(Error::Forbidden)
    );
    f.svc
        .call(secret, "contexts/get", access.clone())
        .await
        .unwrap();
    assert_eq!(
        f.svc.call(secret, "messages/append", send.clone()).await,
        Err(Error::Forbidden)
    );
    let change = |action: &str, role: &str| {
        let mut req = json!({"context_id":f.cid,"session_id":sid,"action":action});
        if !role.is_empty() {
            req["role"] = json!(role)
        }
        f.svc.call(&f.owner, "agents/update", req)
    };
    change("access", "worker").await.unwrap();
    f.svc.call(secret, "messages/append", send).await.unwrap();
    let list = f
        .svc
        .call(&f.owner, "agents/list", access.clone())
        .await
        .unwrap();
    assert_eq!(list["agents"][0]["role"], "worker");
    assert!(!list.to_string().contains(secret));
    let rotated = change("rotate", "").await.unwrap();
    let fresh = rotated["token"].as_str().unwrap();
    assert_eq!(
        f.svc.call(secret, "server_info", json!({})).await,
        Err(Error::Unauthenticated)
    );
    assert_eq!(
        f.svc
            .call(fresh, "contexts/access", access.clone())
            .await
            .unwrap()["session_id"],
        *sid
    );
    change("disable", "").await.unwrap();
    assert_eq!(
        f.svc.call(fresh, "server_info", json!({})).await,
        Err(Error::Unauthenticated)
    );
    change("enable", "").await.unwrap();
    change("access", "none").await.unwrap();
    assert_eq!(
        f.svc.call(fresh, "contexts/get", access).await,
        Err(Error::Forbidden)
    );
    change("retire", "").await.unwrap();
    assert_eq!(change("enable", "").await, Err(Error::Conflict));
    assert_eq!(
        f.svc.call(fresh, "server_info", json!({})).await,
        Err(Error::Unauthenticated)
    );
}
