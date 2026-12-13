//! Helpers for launchers using canonical, authenticated conversation records.
//! The caller owns reviewer assignments, current artifact lookup, complete
//! snapshots and one-shot reservations. No external actions are taken here.
use crate::{Error, Result, ops::messages::validate_record};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub struct MergePolicy {
    pub id: String,
    pub issuer: String,
    pub requester: String,
    /// Required role to authenticated session ID.
    pub reviewers: BTreeMap<String, String>,
    pub checks: Vec<String>,
    pub distinct_reviewers: bool,
    pub forbid_requester_review: bool,
    pub forbid_issuer_review: bool,
}

fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Invalid)
}
fn time(v: &Value) -> Result<DateTime<Utc>> {
    text(v)?.parse().map_err(|_| Error::Invalid)
}
fn contains(v: &Value, s: &str) -> bool {
    v.as_array()
        .is_some_and(|items| items.iter().any(|i| i == s))
}
fn seq(m: &Value) -> Result<u64> {
    m["sequence"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or(Error::Invalid)
}
fn reply(m: &Value, parent: &Value) -> bool {
    m["context_id"] == parent["context_id"]
        && m["envelope"]["reply_to"] == parent["id"]
        && m["envelope"]["task_id"] == parent["envelope"]["task_id"]
}

/// Verify the approvals named by a certificate against the complete set of
/// approval replies to its request through issuance. Use server sequence for ties.
pub fn verify_certificate(
    cert: &Value,
    request: &Value,
    replies: &[Value],
    policy: &MergePolicy,
    artifact: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    if cert["envelope"]["schema"] != "comitia.merge-certificate.v1"
        || request["envelope"]["schema"] != "comitia.request.v1"
    {
        return Err(Error::Invalid);
    }
    validate_record(cert)?;
    validate_record(request)?;
    text(&request["id"])?;
    text(&request["context_id"])?;
    if text(&cert["session_id"])? != policy.issuer
        || text(&request["session_id"])? != policy.requester
    {
        return Err(Error::Forbidden);
    }
    let p = &cert["envelope"]["payload"];
    let req = &request["envelope"]["payload"];
    let issued = time(&p["issued_at"])?;
    let created = time(&request["created_at"])?;
    let sealed = time(&cert["created_at"])?;
    if !reply(cert, request)
        || req["operation"] != "review"
        || p["policy_id"] != policy.id
        || p["artifact_ref"] != artifact
        || !contains(&req["artifact_refs"], artifact)
        || issued < created
        || issued > sealed
        || sealed > now
        || time(&p["expires_at"])? <= now
        || time(&req["deadline"])? <= now
        || policy.reviewers.is_empty()
        || policy.checks.is_empty()
        || policy.checks.iter().any(|s| s.trim().is_empty())
    {
        return Err(Error::Invalid);
    }
    let mut required = HashSet::new();
    for (role, sid) in &policy.reviewers {
        if role.trim().is_empty()
            || sid.trim().is_empty()
            || (!required.insert(sid.as_str()) && policy.distinct_reviewers)
        {
            return Err(Error::Invalid);
        }
    }
    let mut pending = p["approval_ids"]
        .as_array()
        .ok_or(Error::Invalid)?
        .iter()
        .map(text)
        .collect::<Result<HashSet<_>>>()?;
    let mut seen = HashSet::new();
    let mut approvals = BTreeMap::new();
    let mut changes = BTreeMap::new();
    for m in replies {
        let id = text(&m["id"])?;
        if !seen.insert(id)
            || !reply(m, request)
            || m["envelope"]["schema"] != "comitia.approval.v1"
        {
            return Err(Error::Invalid);
        }
        validate_record(m)?;
        let verdict = &m["envelope"]["payload"];
        let sid = text(&m["session_id"])?;
        let at = time(&m["created_at"])?;
        let order = seq(m)?;
        let relevant = contains(&verdict["artifact_refs"], artifact);
        if pending.remove(id) {
            if at < created
                || at > issued
                || order <= seq(request)?
                || order >= seq(cert)?
                || !contains(&req["expected_responders"], sid)
                || !relevant
                || verdict["verdict"] != "approved"
                || policy
                    .checks
                    .iter()
                    .any(|k| !contains(&verdict["checks"], k))
            {
                return Err(Error::Invalid);
            }
            if (policy.forbid_requester_review && sid == policy.requester)
                || (policy.forbid_issuer_review && sid == policy.issuer)
            {
                return Err(Error::Forbidden);
            }
            required.remove(sid);
            let last = approvals.entry(sid).or_insert(0u64);
            *last = (*last).max(order);
        } else if at <= issued && relevant && verdict["verdict"] == "changes-requested" {
            let last = changes.entry(sid).or_insert(0u64);
            *last = (*last).max(order);
        }
    }
    if !pending.is_empty()
        || approvals
            .iter()
            .any(|(s, n)| changes.get(s).is_some_and(|v| v > n))
    {
        return Err(Error::Invalid);
    }
    if !required.is_empty() {
        return Err(Error::Forbidden);
    }
    Ok(())
}

/// Resolve the earliest matching receipt from the assigned merger. Disagreement
/// requires manual reconciliation even if both responses came from that session.
pub fn authoritative_receipt<'a>(
    cert: &Value,
    receipts: &'a [Value],
    merger: &str,
) -> Result<&'a Value> {
    if cert["envelope"]["schema"] != "comitia.merge-certificate.v1" || merger.is_empty() {
        return Err(Error::Invalid);
    }
    text(&cert["id"])?;
    text(&cert["context_id"])?;
    validate_record(cert)?;
    let certificate = &cert["envelope"]["payload"];
    let mut chosen: Option<&Value> = None;
    for m in receipts {
        let p = &m["envelope"]["payload"];
        if m["session_id"] != merger
            || !reply(m, cert)
            || m["envelope"]["schema"] != "comitia.merge-receipt.v1"
            || p["operation_id"] != certificate["consumption_key"]
            || p["head_sha"] != certificate["head_sha"]
            || validate_record(m).is_err()
        {
            continue;
        }
        if let Some(old) = chosen {
            let prev = &old["envelope"]["payload"];
            if prev["status"] != p["status"]
                || prev["merge_sha"].as_str().unwrap_or_default()
                    != p["merge_sha"].as_str().unwrap_or_default()
            {
                return Err(Error::Conflict);
            }
            if seq(old)? <= seq(m)? {
                continue;
            }
        }
        seq(m)?;
        chosen = Some(m);
    }
    chosen.ok_or(Error::NotFound)
}

/// Aggregate a window of messages. Incomplete costs never produce a per-result price.
pub fn evaluation_report(messages: &[Value]) -> Result<Value> {
    let mut ids = HashSet::new();
    let mut costs = BTreeMap::new();
    let mut outcomes = BTreeMap::from([("accepted", 0usize), ("rejected", 0), ("inconclusive", 0)]);
    let (mut criteria, mut skipped, mut costed) = (0, 0, 0usize);
    for m in messages {
        if m["envelope"]["schema"] != "comitia.evaluation-result.v1" {
            continue;
        }
        validate_record(m)?;
        let p = &m["envelope"]["payload"];
        if !ids.insert(text(&p["evaluation_id"])?) {
            return Err(Error::Invalid);
        }
        *outcomes
            .get_mut(text(&p["outcome"])?)
            .ok_or(Error::Invalid)? += 1;
        for c in p["criteria"].as_array().ok_or(Error::Invalid)? {
            criteria += 1;
            if c["outcome"] == "not_run" {
                skipped += 1
            }
        }
        let cost = &p["cost"];
        if !cost.is_null() {
            costed += 1;
            let total = costs.entry(text(&cost["currency"])?).or_insert(0i64);
            *total = total
                .checked_add(cost["amount_micros"].as_i64().unwrap_or_default())
                .ok_or(Error::Invalid)?;
        }
    }
    let n = ids.len();
    let accepted = outcomes["accepted"];
    let costs: Vec<_> = costs
        .into_iter()
        .map(|(currency, total)| {
            let mut metric = json!({"currency":currency,"total_amount_micros":total});
            if costed == n && accepted > 0 {
                metric["cost_per_accepted_result_micros"] = json!(total as f64 / accepted as f64)
            }
            metric
        })
        .collect();
    let mut report = json!({"schema":"comitia.evaluation-report.v1","total_results":n,"outcomes":outcomes,"total_criteria":criteria,
        "evidence_backed_criteria":criteria-skipped,"not_run_criteria":skipped,"costed_results":costed,"uncosted_results":n-costed,"costs":costs});
    if n > 0 {
        report["acceptance_rate"] = json!(accepted as f64 / n as f64)
    }
    Ok(report)
}
