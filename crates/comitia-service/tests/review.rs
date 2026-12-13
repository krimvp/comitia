use comitia_service::{Error, review::*};
use serde_json::{Value, json};

fn example(name: &str) -> Value {
    let builtin: Vec<Value> = serde_json::from_str(include_str!("../builtins.json")).unwrap();
    builtin
        .iter()
        .find(|row| row["id"] == format!("comitia.{name}.v1"))
        .unwrap()["examples"][0]
        .clone()
}

#[test]
fn report_requires_unique_evaluations_and_complete_prices() {
    let mut m = example("evaluation-result");
    let empty = evaluation_report(&[]).unwrap();
    assert!(empty.get("acceptance_rate").is_none());
    m["envelope"]["payload"]["cost"] = json!({"amount_micros":123,"currency":"USD"});
    let one = evaluation_report(&[m.clone(), example("discussion")]).unwrap();
    assert_eq!(one["total_results"], 1);
    assert_eq!(one["costs"][0]["cost_per_accepted_result_micros"], 123.0);
    assert_eq!(
        evaluation_report(&[m.clone(), m.clone()]),
        Err(Error::Invalid)
    );
    let mut second = m.clone();
    second["envelope"]["payload"]["evaluation_id"] = json!("second");
    second["envelope"]["payload"]["cost"]["amount_micros"] = json!(i64::MAX);
    assert_eq!(
        evaluation_report(&[m.clone(), second.clone()]),
        Err(Error::Invalid)
    );
    second["envelope"]["payload"]["cost"] = Value::Null;
    let partial = evaluation_report(&[m, second]).unwrap();
    assert_eq!(partial["uncosted_results"], 1);
    assert!(
        partial["costs"][0]
            .get("cost_per_accepted_result_micros")
            .is_none()
    );
}

fn message(kind: &str, id: &str, sid: &str, seq: u64) -> Value {
    let mut m = example(kind);
    m["context_id"] = json!("context");
    m["id"] = json!(id);
    m["session_id"] = json!(sid);
    m["sequence"] = json!(seq);
    m["created_at"] = json!(format!("2026-01-01T00:00:0{seq}Z"));
    m
}
#[test]
fn authenticated_approvals_expiration_invalidation_and_merger_conflict() {
    let mut cert = message("merge-certificate", "cert", "issuer", 5);
    let mut req = message("request", "request", "author", 1);
    let mut approval = message("approval", "approval", "reviewer", 2);
    let artifact = cert["envelope"]["payload"]["artifact_ref"]
        .as_str()
        .unwrap()
        .to_string();
    let policy = MergePolicy {
        id: "policy".into(),
        issuer: "issuer".into(),
        requester: "author".into(),
        reviewers: [("security".into(), "reviewer".into())].into(),
        checks: vec!["security".into()],
        distinct_reviewers: true,
        forbid_requester_review: true,
        forbid_issuer_review: true,
    };
    cert["envelope"]["reply_to"] = json!("request");
    let payload = &mut cert["envelope"]["payload"];
    payload["approval_ids"] = json!(["approval"]);
    payload["issued_at"] = json!("2026-01-01T00:00:04Z");
    payload["expires_at"] = json!("2026-01-01T00:10:00Z");
    payload["policy_id"] = json!("policy");
    let request = &mut req["envelope"]["payload"];
    request["expected_responders"] = json!(["reviewer"]);
    request["artifact_refs"] = json!([artifact]);
    request["operation"] = json!("review");
    approval["envelope"]["reply_to"] = json!("request");
    approval["envelope"]["payload"]["artifact_refs"] = json!([artifact]);
    approval["envelope"]["payload"]["checks"] = json!(["security"]);
    let now = "2026-01-01T00:00:06Z".parse().unwrap();
    let replies = std::slice::from_ref(&approval);
    verify_certificate(&cert, &req, replies, &policy, &artifact, now).unwrap();
    assert!(verify_certificate(&cert, &req, &[], &policy, &artifact, now).is_err());
    assert!(verify_certificate(&cert, &req, replies, &policy, "different", now).is_err());
    assert!(
        verify_certificate(
            &cert,
            &req,
            replies,
            &policy,
            &artifact,
            now + chrono::Duration::minutes(10)
        )
        .is_err()
    );
    let mut superseded = approval.clone();
    superseded["id"] = json!("updated");
    superseded["sequence"] = json!(3);
    superseded["envelope"]["payload"]["verdict"] = json!("changes-requested");
    superseded["envelope"]["payload"]["blocking_count"] = json!(1);
    assert!(
        verify_certificate(
            &cert,
            &req,
            &[approval, superseded],
            &policy,
            &artifact,
            now
        )
        .is_err()
    );
    let mut receipt = message("merge-receipt", "receipt", "merger", 6);
    receipt["envelope"]["reply_to"] = json!("cert");
    let receipts = [receipt.clone()];
    assert_eq!(
        authoritative_receipt(&cert, &receipts, "merger"),
        Ok(&receipt)
    );
    assert_eq!(
        authoritative_receipt(&cert, &receipts, "other"),
        Err(Error::NotFound)
    );
    let mut conflict = receipt.clone();
    conflict["envelope"]["payload"]["status"] = json!("not_merged");
    conflict["envelope"]["payload"]["merge_sha"] = Value::Null;
    assert_eq!(
        authoritative_receipt(&cert, &[receipt, conflict], "merger"),
        Err(Error::Conflict)
    );
}
