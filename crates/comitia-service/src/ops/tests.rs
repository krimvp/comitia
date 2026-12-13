use crate::{Error, Service, Store};
use comitia_config::{Config, Database};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    api: Service,
    owner: String,
    cid: Value,
    dir: TempDir,
}

impl Fixture {
    async fn open(dir: &TempDir, create: bool) -> Service {
        let cfg = Config {
            production: false,
            database: Database::Sqlite {
                path: dir.path().join("ops.db"),
            },
        };
        Service::new(Store::open(&cfg, create).await.unwrap())
    }
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let api = Self::open(&dir, true).await;
        let boot = api.bootstrap("owner", 86400).await.unwrap();
        let owner = boot["credential"]["Token"].as_str().unwrap().to_owned();
        let ws = api
            .call(&owner, "workspaces/create", json!({"name":"test"}))
            .await
            .unwrap();
        let ctx = api
            .call(
                &owner,
                "contexts/create",
                json!({"create_context":{"workspace_id":ws["workspace"]["id"],"name":"test"}}),
            )
            .await
            .unwrap();
        Self {
            api,
            owner,
            cid: ctx["context"]["id"].clone(),
            dir,
        }
    }
    async fn run(&self, route: &str, body: Value) -> Value {
        self.api.call(&self.owner, route, body).await.unwrap()
    }
    // Keep polling the reader while a writer commits. Timing out a borrowed
    // request future can suspend it with a SQLite read transaction open.
    async fn wait(&self, token: &str, route: &'static str, body: Value) -> crate::Result<Value> {
        let api = self.api.clone();
        let token = token.to_owned();
        tokio::spawn(async move { api.call(&token, route, body).await })
            .await
            .unwrap()
    }
    async fn task(&self, title: &str) -> Value {
        self.run(
            "tasks/create",
            json!({"context_id":self.cid,"task":{"title":title,"operation_id":title}}),
        )
        .await["task"]
            .clone()
    }
}

#[tokio::test]
async fn message_idempotency_replay_budget_and_cursor_isolation() {
    let f = Fixture::new().await;
    for (i, key) in ["first", "second", "third"].iter().enumerate() {
        let body = json!({"context_id":f.cid,"message":{"body":key,"dedupe_key":"same","agent_instance":{"id":key}}});
        let saved = f.run("messages/append", body.clone()).await;
        assert_eq!(saved["message"]["sequence"], i + 1);
        assert_eq!(saved, f.run("messages/append", body.clone()).await);
        let mut changed = body;
        changed["message"]["body"] = json!("changed");
        assert_eq!(
            f.api.call(&f.owner, "messages/append", changed).await,
            Err(Error::Conflict)
        );
    }
    let page = f
        .run(
            "messages/replay",
            json!({"context_id":f.cid,"page":true,"max_bytes":1}),
        )
        .await;
    assert_eq!(page["page"]["messages"].as_array().unwrap().len(), 1);
    assert_eq!(page["page"]["has_more"], true);
    for after in [2, 1] {
        f.run(
            "messages/ack",
            json!({"context_id":f.cid,"agent_instance":"second","after":after}),
        )
        .await;
    }
    let rest = f
        .run(
            "messages/replay",
            json!({"context_id":f.cid,"agent_instance":"second","from_cursor":true}),
        )
        .await;
    assert_eq!(rest["messages"][0]["sequence"], 3);
    assert_eq!(
        f.run("messages/cursor", json!({"context_id":f.cid})).await["cursor"],
        0
    );
    assert_eq!(
        f.api
            .call(
                &f.owner,
                "messages/ack",
                json!({"context_id":f.cid,"after":4})
            )
            .await,
        Err(Error::Invalid)
    );
}

#[tokio::test]
async fn guidance_is_plain_and_revocation_applies_even_to_retries() {
    let f = Fixture::new().await;
    let role = f
        .run(
            "contexts/assign",
            json!({"context_id":f.cid,"name":"reviewer","role":"facilitator","ttl_seconds":300}),
        )
        .await;
    let token = role["token"].as_str().unwrap();
    let note = json!({"context_id":f.cid,"message":{"body":"pause","dedupe_key":"pause"}});
    f.api
        .call(token, "messages/append", note.clone())
        .await
        .unwrap();
    let mut forged = note.clone();
    forged["message"]["agent_instance"] = json!({"id":"worker"});
    assert_eq!(
        f.api.call(token, "messages/append", forged).await,
        Err(Error::Forbidden)
    );
    let event = json!({"context_id":f.cid,"message":{"body":"completed","dedupe_key":"spoof","envelope":{"schema":"comitia.task-event.v1","payload":{}}}});
    assert_eq!(
        f.api.call(&f.owner, "messages/append", event).await,
        Err(Error::Invalid)
    );
    f.run("grants/revoke", json!({"grant_id":role["grant"]["id"]}))
        .await;
    assert_eq!(
        f.api.call(token, "messages/append", note).await,
        Err(Error::Forbidden)
    );
}

#[tokio::test]
async fn receipts_rotate_without_resurrecting_old_attempts() {
    let mut f = Fixture::new().await;
    let task = f.task("build").await;
    let tid = &task["id"];
    let claim = json!({"task_id":tid,"operation_id":"once","lease_seconds":60});
    let first = f.run("tasks/claim", claim.clone()).await;
    f.api = Fixture::open(&f.dir, false).await;
    assert_eq!(task, f.task("build").await);
    let second = f.run("tasks/claim", claim.clone()).await;
    assert_eq!(first["claim"]["task"], second["claim"]["task"]);
    assert!(first["claim"]["token"] != second["claim"]["token"]);
    let mut proof = json!({"context_id":f.cid,"message":{
        "body":"ready","dedupe_key":"result",
        "envelope":{"schema":"comitia.discussion.v1","task_id":tid,"payload":{}},
        "task_fence":{"task_id":tid,"lease_version":1,"claim_token":first["claim"]["token"]}
    }});
    assert_eq!(
        f.api
            .call(&f.owner, "messages/append", proof.clone())
            .await
            .unwrap_err(),
        Error::StaleClaim
    );
    proof["message"]["task_fence"]["claim_token"] = second["claim"]["token"].clone();
    let saved = f.run("messages/append", proof.clone()).await;
    assert_eq!(
        saved["message"]["task_attempt"],
        json!({"task_id":tid,"lease_version":1})
    );
    let renew = json!({"task_id":tid,"lease_version":1,"claim_token":second["claim"]["token"],"operation_id":"renew"});
    f.run("tasks/renew", renew.clone()).await;
    let active = f.run("tasks/renew", renew).await;
    assert_eq!(active["claim"]["task"]["lease_version"], 2);
    assert_eq!(
        f.api
            .call(&f.owner, "tasks/claim", claim)
            .await
            .unwrap_err(),
        Error::Conflict
    );
    let outcome = json!({"task_id":tid,"lease_version":2,"claim_token":active["claim"]["token"],"operation_id":"outcome","reason":"failed test"});
    let failed = f.run("tasks/fail", outcome.clone()).await;
    assert_eq!(failed["task"]["status"], "failed");
    assert_eq!(failed, f.run("tasks/fail", outcome).await);
    assert_eq!(saved, f.run("messages/append", proof).await);
    let events = f
        .run(
            "messages/replay",
            json!({"context_id":f.cid,"schema":"comitia.task-event.v1"}),
        )
        .await;
    let kinds: Vec<_> = events["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["envelope"]["payload"]["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["created", "claimed", "renewed", "failed"]);
    let replay = f.run("messages/replay", json!({"context_id":f.cid})).await;
    assert_eq!(replay["messages"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn concurrent_claims_are_exclusive_and_pages_resume() {
    let f = Fixture::new().await;
    let t = f.task("deploy").await;
    let tid = &t["id"];
    f.task("second").await;
    let claim = json!({"task_id":tid,"claim_instance":{"id":"a"}});
    let (a, b) = tokio::join!(
        f.api.call(&f.owner, "tasks/claim", claim.clone()),
        f.api.call(&f.owner, "tasks/claim", claim.clone())
    );
    assert!(matches!(
        (a, b),
        (Ok(_), Err(Error::Conflict)) | (Err(Error::Conflict), Ok(_))
    ));
    assert_eq!(
        f.api
            .call(
                &f.owner,
                "tasks/recover",
                json!({"task_id":tid,"lease_version":1})
            )
            .await
            .unwrap_err(),
        Error::StaleClaim
    );
    let holder = f
        .run(
            "tasks/recover",
            json!({"task_id":tid,"lease_version":1,"claim_instance":{"id":"a"}}),
        )
        .await;
    f.run(
        "tasks/release",
        json!({"task_id":tid,"lease_version":1,"claim_token":holder["claim"]["token"]}),
    )
    .await;
    let cancelled = f
        .run(
            "tasks/cancel",
            json!({"task_id":tid,"lease_version":2,"reason":"obsolete"}),
        )
        .await;
    assert_eq!(cancelled["task"]["status"], "cancelled");
    let page = f
        .run(
            "tasks/list",
            json!({"context_id":f.cid,"page":true,"limit":1}),
        )
        .await;
    assert_eq!(page["task_page"]["has_more"], true);
    let more = f
        .run(
            "tasks/list",
            json!({"context_id":f.cid,"after_id":page["task_page"]["next_after"]}),
        )
        .await;
    assert_eq!(more["task_page"]["has_more"], false);
    assert_ne!(
        more["task_page"]["tasks"][0]["id"],
        page["task_page"]["tasks"][0]["id"]
    );
}

#[tokio::test]
async fn thread_filters_include_descendants_of_pre_cursor_replies() {
    let f = Fixture::new().await;
    let mut parent = String::new();
    let mut root = String::new();
    for key in ["root", "direct", "grandchild", "unrelated"] {
        let body = json!({"context_id":f.cid,"message":{
            "body":key,"dedupe_key":key,"agent_instance":{"id":"worker"},
            "envelope":{"schema":"comitia.discussion.v1","payload":{},"reply_to":parent}
        }});
        let reply = f.run("messages/append", body).await;
        parent = reply["message"]["id"].as_str().unwrap().to_owned();
        if key == "root" {
            root = parent.clone();
        }
        if key == "grandchild" {
            parent.clear();
        }
    }
    let replay = f
        .run(
            "messages/replay",
            json!({
                "context_id":f.cid,"thread_id":root,"after":2,"page":true,"from_instance":"worker"
            }),
        )
        .await;
    assert_eq!(replay["page"]["messages"].as_array().unwrap().len(), 1);
    assert_eq!(replay["page"]["messages"][0]["body"], "grandchild");
    assert_eq!(replay["page"]["scanned_through"], 4);
}

#[tokio::test]
async fn changes_are_authorized_high_water_marks_and_waits_keep_filters() {
    use std::time::Duration;
    use tokio::time::timeout;

    let f = Fixture::new().await;
    assert_eq!(
        f.run("contexts/changes", json!({"context_id": f.cid}))
            .await,
        json!({"sequence":0})
    );
    for request in [
        json!({"context_id": f.cid, "after":-1}),
        json!({"context_id": f.cid, "unknown":true}),
        json!({"context_id": f.cid, "timeout_seconds":-1}),
    ] {
        assert_eq!(
            f.api.call(&f.owner, "contexts/changes", request).await,
            Err(Error::Invalid)
        );
    }

    let change = f.wait(
        &f.owner,
        "contexts/changes",
        json!({"context_id": f.cid,"after":0}),
    );
    let filtered = f.wait(
        &f.owner,
        "messages/wait",
        json!({"context_id": f.cid, "from_instance":"worker","page":true}),
    );
    tokio::pin!(change, filtered);
    let pending = Duration::from_millis(50);
    let prompt = Duration::from_millis(750);
    assert!(timeout(pending, &mut change).await.is_err());
    assert!(timeout(pending, &mut filtered).await.is_err());
    f.task("signal a task event").await;
    let first = timeout(prompt, change).await.unwrap().unwrap();
    assert_eq!(first["sequence"], 1);
    assert!(first["created_at"].is_string());
    assert!(timeout(pending, &mut filtered).await.is_err());
    f.run(
        "messages/append",
        json!({"context_id":f.cid,"message":{
        "body":"update","dedupe_key":"note","agent_instance":{"id":"worker"}}}),
    )
    .await;
    let page = timeout(prompt, filtered).await.unwrap().unwrap();
    assert_eq!(page["page"]["messages"][0]["sequence"], 2);
    assert_eq!(
        f.run(
            "contexts/changes",
            json!({"context_id": f.cid, "after":2, "timeout_seconds":0})
        )
        .await["sequence"],
        2
    );

    let role = f
        .run(
            "contexts/assign",
            json!({"context_id":f.cid,"name":"reader","role":"observer","ttl_seconds":60}),
        )
        .await;
    let wait = f.wait(
        role["token"].as_str().unwrap(),
        "contexts/changes",
        json!({"context_id":f.cid,"after":2}),
    );
    tokio::pin!(wait);
    assert!(timeout(pending, &mut wait).await.is_err());
    f.run("grants/revoke", json!({"grant_id":role["grant"]["id"]}))
        .await;
    assert_eq!(timeout(prompt, wait).await.unwrap(), Err(Error::Forbidden));
}

#[tokio::test]
async fn unsignalled_sqlite_writer_is_visible_during_wait() {
    use tokio::time::{Duration, timeout};
    let f = Fixture::new().await;
    let independent = Fixture::open(&f.dir, false).await;
    let wait = f.wait(
        &f.owner,
        "contexts/changes",
        json!({"context_id": f.cid, "after":0,"timeout_seconds":10}),
    );
    tokio::pin!(wait);
    assert!(timeout(Duration::from_millis(50), &mut wait).await.is_err());
    let sent = independent
        .call(
            &f.owner,
            "messages/append",
            json!({"context_id":f.cid,"message":{
        "body":"outside","dedupe_key":"external"}}),
        )
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(3), wait)
            .await
            .unwrap()
            .unwrap(),
        json!({"sequence":1,"created_at":sent["message"]["created_at"]})
    );
}

#[tokio::test]
async fn idle_wait_rechecks_expired_access_without_a_write() {
    use tokio::time::{Duration, timeout};
    let f = Fixture::new().await;
    let role = f
        .run(
            "contexts/assign",
            json!({"context_id":f.cid,"name":"reader","role":"observer","ttl_seconds":1}),
        )
        .await;
    let token = role["token"].as_str().unwrap();
    let wait = f.wait(
        token,
        "contexts/changes",
        json!({"context_id":f.cid,"after":0, "timeout_seconds":10}),
    );
    tokio::pin!(wait);
    assert!(timeout(Duration::from_millis(50), &mut wait).await.is_err());
    assert_eq!(
        timeout(Duration::from_secs(3), wait).await.unwrap(),
        Err(Error::Unauthenticated)
    );
}
