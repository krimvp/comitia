"""Exercise the agent registry through authenticated HTTP requests."""
from concurrent.futures import ThreadPoolExecutor
import json
import time

from run import check


def exercise_agents(post, admin, provisioner, issue, cid, second):
    def create(mode, name, role, **args):
        return post(admin, "agents/create", context_id=cid, owner="Platform",
                    name=name, mode=mode, role=role, **args)

    def update(agent, action, context=cid, **args):
        return post(admin, "agents/update", session_id=agent["session_id"],
                    context_id=context, action=action, **args)

    def denied(token):
        post(token, "contexts/list", error="unauthenticated")

    def access(token, agent, can_post):
        result = post(token, "contexts/access", context_id=cid)
        check(result["session_id"] == agent["session_id"] and not result["admin"]
              and result["can_post"] == can_post and not result.get("group_role"),
              "wrong agent identity or permissions")

    native = create("native", "Builder", "worker")
    first = native["token"]
    access(first, native, True)
    post(first, "agents/list", context_id=cid, error="forbidden")
    post(first, "agents/create", context_id=cid, name="Clone", owner="Platform",
         mode="native", role="reader", error="forbidden")
    post(first, "agents/update", context_id=cid, session_id=native["session_id"],
         action="rotate", error="forbidden")
    post(issue("reviewer", ["staff", "leads"]), "agents/list", context_id=cid,
         error="forbidden")
    post(admin, "agents/pending", error="unauthenticated")
    post(provisioner, "agents/list", context_id=cid, error="unauthenticated")
    post(provisioner, "messages/replay", context_id=cid, error="unauthenticated")
    post(admin, "contexts/assign", session_id=native["session_id"], context_id=second,
         role="observer", ttl_seconds=300, error="not_found")
    participants = post(admin, "participants/list", context_id=cid)["participants"]
    principal = next(p["principal_id"] for p in participants if p["session_id"] == native["session_id"])
    post(admin, "sessions/mint", principal_id=principal, ttl_seconds=300, error="forbidden")

    # The second conversation has no messages. A blocked reader must lose
    # access as soon as its credential is replaced.
    update(native, "access", second, role="reader")
    with ThreadPoolExecutor(max_workers=1) as pool:
        waiting = pool.submit(post, first, "messages/wait", context_id=second, after=0,
                              page=True, timeout_seconds=4, error="unauthenticated")
        time.sleep(0.35)
        fresh = update(native, "rotate")["token"]
        waiting.result(timeout=5)
    denied(first)
    access(fresh, native, True)
    post(fresh, "contexts/get", context_id=second)
    update(native, "access", second, role="none")
    post(fresh, "contexts/get", context_id=second, error="forbidden")
    update(native, "owner", owner="Delivery")
    task = post(admin, "tasks/create", context_id=cid, task={"title": "Build"})["task"]["id"]
    post(fresh, "tasks/claim", task_id=task, lease_seconds=300)
    update(native, "disable")
    denied(fresh)
    check(post(admin, "tasks/get", task_id=task)["task"].get("lease_expired"),
          "disabled worker retained its claim")
    post(admin, "tasks/claim", task_id=task, lease_seconds=300)
    update(native, "enable")
    task = post(admin, "tasks/create", context_id=cid, task={"title": "Deploy"})["task"]["id"]
    post(fresh, "tasks/claim", task_id=task, lease_seconds=300)
    update(native, "access", role="reader")
    access(fresh, native, False)
    check(post(admin, "tasks/get", task_id=task)["task"].get("lease_expired"),
          "downgraded worker retained its claim")
    post(fresh, "tasks/claim", task_id=task, error="forbidden")

    external = create("external", "Analyst", "reader", subject="machine", client_id="analysis")
    managed = create("managed", "Publisher", "writer")
    check("token" not in managed and "token" not in external, "signed agent got a local token")
    for subject in ("human", "new-person"):
        create("external", "Duplicate", "reader", subject=subject, client_id="duplicate",
               error="conflict")
    create("external", "Duplicate", "reader", subject="machine", client_id="other", error="conflict")
    create("external", "Duplicate", "reader", subject="other", client_id="analysis", error="conflict")

    # The same groups grant a human write access in one conversation and
    # read access in another. No mismatched machine may fall back to them.
    groups = ["staff", "leads", "engineering"]
    client = managed["client_id"]
    for subject, client_id in [("machine", None), ("machine", "wrong"), ("wrong", "analysis"),
                               ("human", "analysis"), ("machine", client), ("unknown", "unknown")]:
        denied(issue(subject, groups, client_id=client_id))
    denied(issue("machine", "other", client_id="analysis"))
    external_token = issue("machine", groups, client_id="analysis")
    access(external_token, external, False)
    post(external_token, "contexts/get", context_id=second, error="forbidden")
    post(external_token, "agents/list", context_id=cid, error="forbidden")
    update(external, "rotate", error="conflict")
    update(external, "disable")
    denied(external_token)
    update(external, "enable")
    denied(external_token)

    def pending():
        return post(provisioner, "agents/pending")["agents"]

    def sync(generation, subject="publisher", **args):
        return post(provisioner, "agents/sync", session_id=managed["session_id"],
                    generation=generation, subject=subject, **args)

    jobs = pending()
    check(len(jobs) == 1 and jobs[0]["client_id"] == client and jobs[0]["generation"] == 1
          and jobs[0]["action"] == "create", "wrong provisioning request")
    token = issue("publisher", groups, client_id=client)
    denied(token)
    sync(1, "human", error="conflict")
    sync(1, "machine", error="conflict")
    sync(1)
    sync(1)  # Retries are idempotent.
    check(not pending(), "synchronized agent still pending")
    access(token, managed, True)
    post(token, "tasks/claim", task_id=task, error="forbidden")
    post(token, "messages/append", context_id=cid,
         message={"dedupe_key": "publication", "body": "Ready"})
    update(managed, "rotate")
    denied(token)
    sync(1, error="conflict")
    sync(2, "substitute", error="conflict")
    check(pending()[0]["action"] == "rotate", "stale confirmation discarded rotation")
    update(managed, "disable")
    sync(2, error="conflict")
    sync(3)
    denied(token)
    update(managed, "enable")
    denied(issue("publisher", groups, client_id=client))
    sync(4)
    denied(token)
    update(managed, "rotate")
    sync(5)
    denied(token)
    # Access tokens carry whole-second timestamps. Issue after the cutoff.
    time.sleep(1.05)
    access(issue("machine", groups, client_id="analysis"), external, False)
    replacement = issue("publisher", groups, client_id=client)
    access(replacement, managed, True)
    post(admin, "sessions/revoke", session_id=managed["session_id"])
    denied(replacement)
    check(pending()[0]["action"] == "retire", "session revocation did not request retirement")
    sync(6)
    update(managed, "enable", error="conflict")
    denied(issue("publisher", groups, client_id=client))
    update(external, "retire")
    denied(issue("machine", groups, client_id="analysis"))
    check(not pending(), "unexpected provisioning work")

    post(fresh, "instances/resume", context_id=cid,
         instance={"id": "test-runner"}, resume={"checkpoint": "one"})
    listing = post(admin, "agents/list", context_id=cid)
    cursor = ""
    for i, item in enumerate(listing["agents"]):
        page = post(admin, "agents/list", context_id=cid, after_id=cursor, limit=1)
        check(page["agents"] == [item] and page["has_more"] == (i+1 < len(listing["agents"])),
              "paginated agent metadata mismatch")
        cursor = page["next_after"]
    entries = {a["session_id"]: a for a in listing["agents"]}
    check(entries[native["session_id"]]["owner"] == "Delivery" and
          entries[native["session_id"]]["role"] == "reader", "agent metadata")
    check(entries[native["session_id"]]["instances"][0]["id"] == "test-runner" and
          not entries[external["session_id"]]["instances"], "incorrect agent presence")
    check(all(0 < len(a["activity"]) <= 10 for a in listing["agents"]), "agent activity")
    check(entries[managed["session_id"]]["status"] == "retired", "retirement missing")
    audit = post(admin, "audit/list", context_id=cid)["events"]
    check(any(e["operation"] == "messages/append" and e["authentication"] == "oidc"
              and e["session_id"] == managed["session_id"] for e in audit), "machine attribution")
    metadata = json.dumps([listing, audit, jobs])
    check(not any(secret in metadata for secret in [provisioner, first, fresh, token, external_token]),
          "credential exposed in registry or audit")
