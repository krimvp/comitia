//! Built-in payloads are validated without replacing their JSON. This keeps
//! optional fields and array order in the deduplication identity and in replay.
use super::*;
use chrono::{DateTime, Utc};
use std::collections::HashSet;

const REQUEST: &str = "comitia.request.v1";
const RECEIPT: &str = "comitia.receipt.v1";
const APPROVAL: &str = "comitia.approval.v1";
const CERTIFICATE: &str = "comitia.merge-certificate.v1";
const MERGE_RECEIPT: &str = "comitia.merge-receipt.v1";
const STATUS: &str = "comitia.task-status.v1";

fn check(valid: bool) -> Result<()> {
    valid.then_some(()).ok_or(Error::Invalid)
}

fn fields(value: &Value, allowed: &[&str]) -> Result<()> {
    let object = value.as_object().ok_or(Error::Invalid)?;
    check(object.keys().all(|k| allowed.contains(&k.as_str())))
}

fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Invalid)
}

fn optional(v: &Value) -> Result<&str> {
    if v.is_null() {
        Ok("")
    } else {
        v.as_str().ok_or(Error::Invalid)
    }
}

fn strings(v: &Value) -> Result<Vec<&str>> {
    if v.is_null() {
        return Ok(vec![]);
    }
    v.as_array()
        .ok_or(Error::Invalid)?
        .iter()
        .map(text)
        .collect()
}

fn nonempty(v: &Value) -> Result<Vec<&str>> {
    let values = strings(v)?;
    check(!values.is_empty())?;
    Ok(values)
}

fn unique(v: &Value) -> Result<Vec<&str>> {
    let values = nonempty(v)?;
    check(values.len() <= 64 && values.iter().collect::<HashSet<_>>().len() == values.len())?;
    Ok(values)
}

fn optional_evidence(v: &Value) -> Result<()> {
    if !v.is_null() {
        for value in v.as_array().ok_or(Error::Invalid)? {
            optional(value)?;
        }
    }
    Ok(())
}

fn instant(v: &Value) -> Result<DateTime<Utc>> {
    let s = text(v)?;
    check(s.as_bytes().get(10) == Some(&b'T') && !s.ends_with('z'))?;
    let time = DateTime::parse_from_rfc3339(s).map_err(|_| Error::Invalid)?;
    check(time.timestamp_subsec_nanos() < 1_000_000_000)?;
    Ok(time.with_timezone(&Utc))
}

fn sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn exact(reference: &str) -> Result<()> {
    let (scheme, value) = reference.split_once(':').ok_or(Error::Invalid)?;
    check(
        !value.is_empty()
            && reference.len() <= 512
            && !reference
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
            && scheme
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_lowercase)
            && scheme
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-".contains(&b)),
    )?;
    match scheme {
        "git" => check(sha(value)),
        "pr" => {
            let (repo, rest) = value.split_once('#').ok_or(Error::Invalid)?;
            let (owner, name) = repo.split_once('/').ok_or(Error::Invalid)?;
            let (number, digest) = rest.split_once('@').ok_or(Error::Invalid)?;
            check(
                !owner.is_empty()
                    && !name.is_empty()
                    && !name.contains('/')
                    && !repo.contains('@')
                    && !number.is_empty()
                    && !number.starts_with('0')
                    && number.bytes().all(|b| b.is_ascii_digit())
                    && sha(digest),
            )
        }
        _ => Ok(()),
    }
}

fn references(v: &Value, required: bool) -> Result<()> {
    let refs = strings(v)?;
    check(!required || !refs.is_empty())?;
    refs.into_iter().try_for_each(exact)
}

fn task_or_artifacts(env: &Envelope) -> Result<()> {
    let refs = &env.payload["artifact_refs"];
    if env.task_id.is_empty() {
        references(refs, true)?;
    } else if !refs.is_null() {
        nonempty(refs)?;
    }
    Ok(())
}

pub(super) fn validate(env: &Envelope, body: &str) -> Result<()> {
    let p = &env.payload;
    let task = !env.task_id.is_empty();
    match env.schema.as_str() {
        DISCUSSION => {
            fields(p, &[])?;
            check(!body.trim().is_empty())?;
        }
        "comitia.assignment.v1" => {
            fields(p, &["instructions", "acceptance_criteria"])?;
            check(task)?;
            text(&p["instructions"])?;
            nonempty(&p["acceptance_criteria"])?;
        }
        "comitia.work-submitted.v1" => {
            fields(p, &["artifact_refs", "summary"])?;
            nonempty(&p["artifact_refs"])?;
            text(&p["summary"])?;
            task_or_artifacts(env)?;
        }
        "comitia.review-request.v1" => {
            fields(p, &["artifact_refs", "checks"])?;
            check(task)?;
            nonempty(&p["artifact_refs"])?;
            nonempty(&p["checks"])?;
        }
        "comitia.blocker.v1" => {
            fields(p, &["reason", "needs"])?;
            check(task)?;
            text(&p["reason"])?;
            nonempty(&p["needs"])?;
        }
        "comitia.finding.v1" => {
            fields(
                p,
                &["summary", "severity", "priority", "size", "evidence_refs"],
            )?;
            text(&p["summary"])?;
            check(matches!(
                text(&p["severity"])?,
                "info" | "warning" | "error"
            ))?;
            check(
                p["priority"].is_null()
                    || matches!(text(&p["priority"])?, "P0" | "P1" | "P2" | "P3"),
            )?;
            check(p["size"].is_null() || matches!(text(&p["size"])?, "S" | "M" | "L"))?;
            optional_evidence(&p["evidence_refs"])?;
        }
        "comitia.stance.v1" => {
            fields(p, &["stance", "note"])?;
            check(
                !env.reply_to.is_empty()
                    && matches!(text(&p["stance"])?, "agree" | "refine" | "disagree"),
            )?;
            if !p["note"].is_null() {
                text(&p["note"])?;
            }
        }
        "comitia.verification-result.v1" => {
            fields(
                p,
                &[
                    "status",
                    "checks",
                    "reason",
                    "evidence_refs",
                    "artifact_refs",
                ],
            )?;
            nonempty(&p["checks"])?;
            optional(&p["reason"])?;
            task_or_artifacts(env)?;
            match text(&p["status"])? {
                "passed" | "failed" => {
                    nonempty(&p["evidence_refs"])?;
                }
                "not_run" => {
                    text(&p["reason"])?;
                    optional_evidence(&p["evidence_refs"])?;
                }
                _ => return Err(Error::Invalid),
            }
        }
        APPROVAL => {
            fields(
                p,
                &[
                    "artifact_refs",
                    "checks",
                    "verdict",
                    "blocking_count",
                    "summary",
                ],
            )?;
            references(&p["artifact_refs"], true)?;
            nonempty(&p["checks"])?;
            optional(&p["summary"])?;
            let count = p["blocking_count"].as_i64().ok_or(Error::Invalid)?;
            check(matches!(
                (text(&p["verdict"])?, count),
                ("approved", 0) | ("changes-requested", 1..)
            ))?;
        }
        REQUEST => {
            fields(
                p,
                &[
                    "operation",
                    "instructions",
                    "expected_responders",
                    "deadline",
                    "artifact_refs",
                ],
            )?;
            text(&p["operation"])?;
            text(&p["instructions"])?;
            unique(&p["expected_responders"])?;
            instant(&p["deadline"])?;
            references(&p["artifact_refs"], false)?;
        }
        RECEIPT => {
            fields(p, &["status", "result_refs", "reason"])?;
            let status = text(&p["status"])?;
            check(matches!(status, "accepted" | "rejected" | "completed"))?;
            let reason = optional(&p["reason"])?;
            check(status != "rejected" || !reason.trim().is_empty())?;
            references(&p["result_refs"], status == "completed")?;
        }
        STATUS => {
            fields(
                p,
                &["state", "summary", "child_context_id", "blockers", "links"],
            )?;
            check(
                task && text(&p["summary"])?.len() <= 4096
                    && optional(&p["child_context_id"])?.len() <= 128,
            )?;
            check(matches!(
                text(&p["state"])?,
                "planned" | "in_progress" | "blocked" | "review" | "done" | "failed" | "cancelled"
            ))?;
            for field in ["blockers", "links"] {
                let items = strings(&p[field])?;
                check(items.len() <= 64 && items.iter().all(|s| s.len() <= 1024))?;
            }
        }
        CERTIFICATE => {
            fields(
                p,
                &[
                    "policy_id",
                    "artifact_ref",
                    "head_sha",
                    "approval_ids",
                    "issued_at",
                    "expires_at",
                    "consumption_key",
                ],
            )?;
            text(&p["policy_id"])?;
            text(&p["consumption_key"])?;
            unique(&p["approval_ids"])?;
            let artifact = text(&p["artifact_ref"])?;
            let head = text(&p["head_sha"])?;
            exact(artifact)?;
            check(
                artifact.starts_with("pr:") && sha(head) && artifact.ends_with(&format!("@{head}")),
            )?;
            check(instant(&p["expires_at"])? > instant(&p["issued_at"])?)?;
        }
        MERGE_RECEIPT => {
            fields(
                p,
                &[
                    "operation_id",
                    "status",
                    "head_sha",
                    "merge_sha",
                    "evidence_refs",
                ],
            )?;
            text(&p["operation_id"])?;
            let commit = optional(&p["merge_sha"])?;
            check(
                sha(text(&p["head_sha"])?)
                    && match text(&p["status"])? {
                        "merged" => sha(commit),
                        "not_merged" => commit.is_empty(),
                        _ => false,
                    },
            )?;
            references(&p["evidence_refs"], true)?;
        }
        "comitia.evaluation-result.v1" => {
            check(task)?;
            evaluation(p)?;
        }
        "comitia.execution-event.v1" => {
            check(task)?;
            execution(p)?;
        }
        // This includes task-event.v1, which only a committed transition issues.
        _ => return Err(Error::Invalid),
    }
    Ok(())
}

fn currency(value: &str) -> bool {
    value.len() == 3 && value.bytes().all(|b| b.is_ascii_uppercase())
}

fn evaluation(p: &Value) -> Result<()> {
    fields(
        p,
        &["evaluation_id", "grader", "cost", "criteria", "outcome"],
    )?;
    text(&p["evaluation_id"])?;
    let grader = &p["grader"];
    fields(grader, &["id", "kind"])?;
    text(&grader["id"])?;
    check(matches!(
        text(&grader["kind"])?,
        "human" | "agent" | "automated"
    ))?;
    let mut names = HashSet::new();
    let mut outcome = "accepted";
    for item in p["criteria"].as_array().ok_or(Error::Invalid)? {
        fields(item, &["name", "outcome", "evidence_refs", "reason"])?;
        check(names.insert(text(&item["name"])?.trim()))?;
        optional(&item["reason"])?;
        match text(&item["outcome"])? {
            "passed" => {
                nonempty(&item["evidence_refs"])?;
            }
            "failed" => {
                nonempty(&item["evidence_refs"])?;
                outcome = "rejected";
            }
            "not_run" => {
                text(&item["reason"])?;
                optional_evidence(&item["evidence_refs"])?;
                if outcome != "rejected" {
                    outcome = "inconclusive";
                }
            }
            _ => return Err(Error::Invalid),
        }
    }
    check(!names.is_empty() && p["outcome"] == outcome)?;
    let cost = &p["cost"];
    if !cost.is_null() {
        fields(cost, &["amount_micros", "currency"])?;
        check(
            currency(text(&cost["currency"])?)
                && (cost["amount_micros"].is_null()
                    || cost["amount_micros"].as_i64().is_some_and(|n| n >= 0)),
        )?;
    }
    Ok(())
}

fn execution(p: &Value) -> Result<()> {
    fields(
        p,
        &[
            "run_id",
            "kind",
            "event_sequence",
            "occurred_at",
            "provider",
            "model",
            "tool_name",
            "input_tokens",
            "output_tokens",
            "cached_input_tokens",
            "reasoning_tokens",
            "duration_ms",
            "cost_micros",
            "currency",
            "cost_source",
            "status",
            "dimensions",
        ],
    )?;
    text(&p["run_id"])?;
    check(p["event_sequence"].as_i64().is_some_and(|n| n > 0))?;
    optional(&p["provider"])?;
    let model = optional(&p["model"])?;
    let tool = optional(&p["tool_name"])?;
    let status = optional(&p["status"])?;
    check(matches!(status, "" | "succeeded" | "failed" | "cancelled"))?;
    if !optional(&p["occurred_at"])?.is_empty() {
        instant(&p["occurred_at"])?;
    }
    let mut measured = false;
    for name in [
        "input_tokens",
        "output_tokens",
        "cached_input_tokens",
        "reasoning_tokens",
        "duration_ms",
        "cost_micros",
    ] {
        if !p[name].is_null() {
            check(p[name].as_i64().is_some_and(|n| n >= 0))?;
            measured = true;
        }
    }
    if !p["dimensions"].is_null() {
        let dims = p["dimensions"].as_object().ok_or(Error::Invalid)?;
        check(dims.len() <= 32)?;
        for (k, v) in dims {
            check(!k.trim().is_empty())?;
            text(v)?;
        }
    }
    let code = optional(&p["currency"])?;
    let source = optional(&p["cost_source"])?;
    if p["cost_micros"].is_null() {
        check(code.is_empty() && source.is_empty())?;
    } else {
        check(
            currency(code) && matches!(source, "provider_reported" | "estimated" | "configured"),
        )?;
    }
    check(match text(&p["kind"])? {
        "run_started" => true,
        "run_finished" => !status.is_empty(),
        "model_usage" => !model.trim().is_empty() && measured,
        "tool_usage" => !tool.trim().is_empty(),
        _ => false,
    })
}

async fn stored(db: &mut Db, cid: &str, mid: &str) -> Result<Envelope> {
    check(!mid.is_empty())?;
    let row = db
        .one(
            "SELECT envelope FROM messages WHERE context_id=$1 AND id=$2",
            &[cid, mid],
        )
        .await?
        .ok_or(Error::Invalid)?;
    read_json(row.optional(0)?.ok_or(Error::Invalid)?)
}

// Time and database-dependent rules run only for new messages. An authorized
// retry can recover a receipt even after its original deadline has elapsed.
pub(super) async fn correlate(db: &mut Db, cid: &str, sid: &str, env: &Envelope) -> Result<()> {
    let p = &env.payload;
    match env.schema.as_str() {
        REQUEST => {
            check(instant(&p["deadline"])? > db.now)?;
            for responder in unique(&p["expected_responders"])? {
                check(addressable(db, responder, cid, READ).await?)?;
            }
        }
        STATUS => {
            let child = optional(&p["child_context_id"])?;
            if !child.is_empty() {
                let row=db.one("SELECT task_id FROM context_parents WHERE context_id=$1 AND parent_context_id=$2",&[child,cid])
                    .await?.ok_or(Error::Invalid)?;
                check(row.optional(0)?.is_none_or(|task| task == env.task_id))?;
            }
        }
        RECEIPT | CERTIFICATE | MERGE_RECEIPT => {
            let parent = stored(db, cid, &env.reply_to).await?;
            check(parent.task_id == env.task_id)?;
            if env.schema == MERGE_RECEIPT {
                check(
                    parent.schema == CERTIFICATE
                        && p["head_sha"] == parent.payload["head_sha"]
                        && p["operation_id"] == parent.payload["consumption_key"],
                )?;
            } else {
                check(parent.schema == REQUEST)?;
                if env.schema == RECEIPT {
                    if !unique(&parent.payload["expected_responders"])?.contains(&sid) {
                        return Err(Error::Forbidden);
                    }
                    check(instant(&parent.payload["deadline"])? > db.now)?;
                } else {
                    // Correlation does not attest to an external merge policy.
                    for id in unique(&p["approval_ids"])? {
                        let approval = stored(db, cid, id).await?;
                        check(
                            approval.schema == APPROVAL
                                && approval.reply_to == env.reply_to
                                && approval.task_id == env.task_id,
                        )?;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}
