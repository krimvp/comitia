use super::*;
use crate::{Service, Store};
use comitia_config::{Config, Database};

#[test]
fn builtins_allow_only_known_payload_fields() {
    for (kind, payload) in [
        ("discussion", json!({})),
        (
            "assignment",
            json!({"instructions":"test","acceptance_criteria":["passes"]}),
        ),
        (
            "work-submitted",
            json!({"summary":"ready","artifact_refs":["report"]}),
        ),
        (
            "review-request",
            json!({"checks":["test"],"artifact_refs":["report"]}),
        ),
        ("blocker", json!({"reason":"blocked","needs":["input"]})),
        ("finding", json!({"summary":"problem","severity":"error"})),
        ("stance", json!({"stance":"agree"})),
        (
            "verification-result",
            json!({"checks":["test"],"status":"not_run","reason":"missing"}),
        ),
        (
            "task-status",
            json!({"summary":"planning","state":"planned"}),
        ),
        (
            "evaluation-result",
            json!({"grader":{"kind":"agent","id":"a"},"evaluation_id":"e","criteria":[{"name":"quality","outcome":"passed","evidence_refs":["report"]}],"outcome":"accepted"}),
        ),
        (
            "execution-event",
            json!({"run_id":"run","kind":"model_usage","event_sequence":1,"model":"model","input_tokens":42}),
        ),
    ] {
        let mut env = Envelope::new(&format!("comitia.{kind}.v1"), "task".into(), payload);
        env.reply_to = "message".into();
        assert!(protocol::validate(&env, "text").is_ok(), "{kind}");
        env.payload["extra"] = json!(true);
        assert_eq!(
            protocol::validate(&env, "text"),
            Err(Error::Invalid),
            "{kind}"
        );
    }
}

#[test]
fn fail_closed_for_unknown_reserved_and_malformed_payloads() {
    for (kind, payload) in [
        ("unknown", json!({})),
        ("task-event", json!({"kind":"complete"})),
        ("discussion", json!(null)),
        (
            "assignment",
            json!({"instructions":"test","acceptance_criteria":[" "]}),
        ),
        (
            "execution-event",
            json!({"run_id":"r","kind":"run_started","event_sequence":1,"input_tokens":-1}),
        ),
        (
            "approval",
            json!({"artifact_refs":["artifact:one"],"verdict":"approved","checks":["test"],"blocking_count":1}),
        ),
        (
            "receipt",
            json!({"status":"completed","result_refs":["git:main"]}),
        ),
        (
            "request",
            json!({"operation":"review","instructions":"test","expected_responders":["a","a"],"deadline":"2099-01-01T00:00:00Z"}),
        ),
        (
            "work-submitted",
            json!({"summary":"ready","artifact_refs":["report"]}),
        ),
    ] {
        let env = Envelope::new(&format!("comitia.{kind}.v1"), String::new(), payload);
        assert_eq!(
            protocol::validate(&env, "text"),
            Err(Error::Invalid),
            "{kind}"
        );
    }
}

#[tokio::test]
async fn correlated_messages_use_authorized_sessions_and_recover_after_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        production: false,
        database: Database::Sqlite {
            path: dir.path().join("test.db"),
        },
    };
    let store = Store::open(&cfg, true).await.unwrap();
    let api = Service::new(store.clone());
    let boot = api.bootstrap("owner", 86400).await.unwrap();
    let owner = boot["credential"]["Token"].as_str().unwrap();
    let ws = api
        .call(owner, "workspaces/create", json!({"name":"test"}))
        .await
        .unwrap();
    let ctx = api
        .call(
            owner,
            "contexts/create",
            json!({"create_context":{"workspace_id":ws["workspace"]["id"],"name":"test"}}),
        )
        .await
        .unwrap();
    let cid = &ctx["context"]["id"];
    let role = api
        .call(
            owner,
            "contexts/assign",
            json!({"context_id":cid,"name":"other","role":"observer","ttl_seconds":300}),
        )
        .await
        .unwrap();
    let task = api
        .call(
            owner,
            "tasks/create",
            json!({"context_id":cid,"task":{"title":"t"}}),
        )
        .await
        .unwrap();
    let tid = &task["task"]["id"];
    let child = api
        .call(
            owner,
            "contexts/create-child",
            json!({"child_context":{"parent_context_id":cid,"name":"child","task_id":tid}}),
        )
        .await
        .unwrap();
    let mut db = store.begin(true).await.unwrap();
    let a = crate::auth::authenticate(&mut db, owner).await.unwrap();
    let other = crate::auth::authenticate(&mut db, role["token"].as_str().unwrap())
        .await
        .unwrap();
    let post = |key: &str, env: &Value| {
        decode::<Append>(json!({"context_id":cid,"message":{"dedupe_key":key,"envelope":env}}))
            .unwrap()
    };
    let mut status = json!({"schema":"comitia.task-status.v1","task_id":tid,"payload":{"state":"planned","summary":"ready","child_context_id":cid}});
    assert_eq!(
        append(&mut db, &a, post("status", &status)).await,
        Err(Error::Invalid)
    );
    status["payload"]["child_context_id"] = child["context"]["id"].clone();
    assert!(status["payload"]["child_context_id"].is_string());
    append(&mut db, &a, post("status", &status)).await.unwrap();

    let deadline = db.now + chrono::Duration::minutes(1);
    let mut request = json!({"schema":"comitia.request.v1","task_id":tid,"payload":{"operation":"review","instructions":"check","expected_responders":["missing"],"deadline":timestamp(deadline)}});
    assert_eq!(
        append(&mut db, &a, post("req", &request)).await,
        Err(Error::Invalid)
    );
    request["payload"]["expected_responders"] = json!([other.sid]);
    let other_req = append(&mut db, &a, post("other", &request)).await.unwrap();
    let mut receipt = json!({"schema":"comitia.receipt.v1","task_id":tid,"reply_to":other_req["message"]["id"],"payload":{"status":"completed","result_refs":["artifact:done"]}});
    assert_eq!(
        append(&mut db, &a, post("reply", &receipt)).await,
        Err(Error::Forbidden)
    );
    request["payload"]["expected_responders"] = json!([a.sid]);
    let req = append(&mut db, &a, post("req", &request)).await.unwrap();
    let rid = &req["message"]["id"];
    receipt["reply_to"] = rid.clone();
    let reply = append(&mut db, &a, post("reply", &receipt)).await.unwrap();

    let sha = "a".repeat(40);
    let artifact = format!("pr:owner/repo#1@{sha}");
    let approval = json!({"schema":"comitia.approval.v1","task_id":tid,"reply_to":rid,"payload":{"artifact_refs":[artifact],"verdict":"approved","checks":["ci"],"blocking_count":0}});
    let approved = append(&mut db, &a, post("approve", &approval))
        .await
        .unwrap();
    let mut cert = json!({"schema":"comitia.merge-certificate.v1","task_id":tid,"reply_to":other_req["message"]["id"],"payload":{"policy_id":"policy","consumption_key":"key","head_sha":sha,"artifact_ref":artifact,"issued_at":timestamp(db.now),"expires_at":timestamp(deadline),"approval_ids":[approved["message"]["id"]]}});
    assert_eq!(
        append(&mut db, &a, post("cert", &cert)).await,
        Err(Error::Invalid)
    );
    cert["reply_to"] = rid.clone();
    let issued = append(&mut db, &a, post("cert", &cert)).await.unwrap();
    let mut merge = json!({"schema":"comitia.merge-receipt.v1","task_id":tid,"reply_to":issued["message"]["id"],"payload":{"head_sha":sha,"status":"not_merged","evidence_refs":["report:ci"],"operation_id":"wrong"}});
    assert_eq!(
        append(&mut db, &a, post("merge", &merge)).await,
        Err(Error::Invalid)
    );
    merge["payload"]["operation_id"] = json!("key");
    append(&mut db, &a, post("merge", &merge)).await.unwrap();

    db.now = deadline;
    assert_eq!(append(&mut db, &a, post("req", &request)).await, Ok(req));
    assert_eq!(
        append(&mut db, &a, post("reply", &receipt)).await,
        Ok(reply)
    );
    assert_eq!(
        append(&mut db, &a, post("late-request", &request)).await,
        Err(Error::Invalid)
    );
    assert_eq!(
        append(&mut db, &a, post("late-reply", &receipt)).await,
        Err(Error::Invalid)
    );
}

#[test]
fn discovered_examples_match_the_client_payload_validators() {
    assert_eq!(BUILTINS.len(), 17);
    for descriptor in BUILTINS.iter() {
        let examples = descriptor["examples"].as_array().unwrap();
        assert!(!examples.is_empty());
        for example in examples {
            let env: Envelope = serde_json::from_value(example["envelope"].clone()).unwrap();
            assert_eq!(env.schema, descriptor["id"]);
            let body = example["body"].as_str().unwrap_or_default();
            assert_eq!(
                protocol::validate(&env, body).is_ok(),
                env.schema != TASK_EVENT,
                "{}",
                env.schema
            );
        }
    }
}
